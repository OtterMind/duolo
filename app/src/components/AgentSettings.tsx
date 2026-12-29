import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ChevronRight, Plus, Trash2, TriangleAlert, X } from "lucide-react";

import { useT } from "../i18n";
import {
  api,
  type AcpListing,
  type AgentUpdates,
  type Check,
  type CustomAgent,
  type LaunchSettings,
  type Permission,
} from "../lib/api";
import { agentOptions, canSetUp, type AgentOption } from "../lib/agents";
import { isOlder, offeredRelease, requestAgentUpdate } from "../lib/agentUpdates";
import { useFreshEnv } from "../lib/useEnvironment";
import {
  agentPermission,
  loadLaunchSettings,
  permissionHint,
  permissionName,
  permissionsOf,
  PERMISSIONS,
  quotesClosed,
  saveLaunchSettings,
} from "../lib/permissions";
import { useHosts } from "../lib/hosts";
import { agentEnabled, allPlugins, loadHostAgents, loadPlugins, pluginsOn, usePluginsRevision } from "../lib/plugins";
import { requestInstall, requestSetup } from "../lib/setup";
import { AgentIcon } from "./AgentIcon";
import { CopyCommand, FOLD_MISSING } from "./AgentMenu";
import { LocateAgent } from "./LocateAgent";

/**
 * Settings' "Agents": how much agents may do without asking (one setting for all, the levels listed), and for each
 * agent its own permission, extra arguments and environment variables (a one-line summary, opened to edit). Each row
 * also says whether the agent is installed, which version and whether a newer one is out, and offers to install,
 * update or sign in (as the guide's first step does): installed ones first, those not installed folded behind one row
 * when many. The newest releases are the background check's (`agent_updates.rs`), not asked again here: opening the
 * page costs no network. Rules in `crates/duolo-engine/src/permissions.rs`.
 */
export function AgentSettings({
  env,
  onRefreshEnv,
  onError,
}: {
  env: Check[] | null;
  onRefreshEnv(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  // An agent installed or updated outside Duolo (a terminal, its own updater) shows as it is now.
  useFreshEnv(onRefreshEnv);
  const [settings, setSettings] = useState<LaunchSettings | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [releases, setReleases] = useState<AgentUpdates | null>(null);
  const [checkUpdates, setCheckUpdates] = useState<boolean | null>(null);
  usePluginsRevision();
  // What the environment check found for each one; none while it runs, or for an agent it doesn't list.
  const options = new Map(agentOptions(env).map((a) => [a.id, a]));
  const checks = new Map((env ?? []).filter((c) => c.kind === "agent").map((c) => [c.agent, c]));
  const rank = (o: AgentOption | undefined) => (!o || o.installed ? 0 : o.app || o.part || o.tooOld ? 1 : 2);
  const agents = allPlugins()
    .filter((p) => p.id !== "shell" && agentEnabled(p.id))
    .sort((a, b) => rank(options.get(a.id)) - rank(options.get(b.id)));
  // Folded: those not installed, except one too old, one whose desktop app or another part is installed, and the one opened.
  const kept = (id: string) => rank(options.get(id)) < 2 || id === open;
  const folded = agents.filter((p) => !kept(p.id)).length;
  const showMissing = expanded || folded < FOLD_MISSING || agents.every((p) => options.get(p.id)?.installed === false);
  const shown = showMissing ? agents : agents.filter((p) => kept(p.id));
  // Agents are added on this computer, or on a connected remote host (which has agents of its own).
  const connected = useHosts().filter((h) => h.status.state === "connected");
  const [where, setWhere] = useState<string | undefined>(undefined);
  const host = connected.find((h) => h.id === where);

  useEffect(() => {
    loadLaunchSettings().then(setSettings, onError);
    api.checkAgentUpdates().then(setCheckUpdates, onError);
  }, [onError]);
  // The background check's newest releases, and each later check's.
  useEffect(() => {
    const unlisten = listen<AgentUpdates>("agent-updates", (e) => setReleases(e.payload));
    void api.agentUpdates().then(setReleases, () => {});
    return () => void unlisten.then((f) => f());
  }, []);

  const save = (next: LaunchSettings) => {
    setSettings(next);
    saveLaunchSettings(next).catch(onError);
  };

  if (!settings) return <p className="settings-hint">{t("common.pleaseWait")}</p>;
  return (
    <>
      <div className="settings-group-title">{t("agentSettings.permission")}</div>
      <div className="settings-card settings-choices" role="radiogroup" aria-label={t("agentSettings.permission")}>
        {PERMISSIONS.map((p) => (
          <label key={p} className="settings-row settings-choice">
            <input
              type="radio"
              name="agent-permission"
              checked={settings.permission === p}
              onChange={() => save({ ...settings, permission: p as Permission })}
            />
            <span className="grow">
              {permissionName(t, p)}
              <span className="settings-hint">{permissionHint(t, p)}</span>
            </span>
          </label>
        ))}
      </div>
      {settings.permission === "full" && (
        <div className="settings-note is-danger">
          <TriangleAlert size={13} strokeWidth={1.75} />
          <span className="grow">{t("agentSettings.fullWarning")}</span>
        </div>
      )}
      <p className="settings-hint settings-after">{t("agentSettings.scheduled")}</p>
      <div className="settings-group-title">{t("agentSettings.each")}</div>
      <div className="settings-card settings-folds">
        {shown.map((p) => (
          <AgentLaunch
            key={p.id}
            agent={p.id}
            option={options.get(p.id)}
            check={checks.get(p.id)}
            latest={releases ? offeredRelease(releases, p.id) : undefined}
            name={p.name}
            custom={p.custom}
            chatOnly={p.chatOnly}
            settings={settings}
            open={open === p.id}
            onToggle={() => setOpen((o) => (o === p.id ? null : p.id))}
            onSave={save}
            onRefreshEnv={onRefreshEnv}
            onError={onError}
          />
        ))}
        {!showMissing && (
          <div className="settings-fold">
            <button className="settings-fold-head" onClick={() => setExpanded(true)}>
              <ChevronRight size={14} strokeWidth={1.75} className="dim" />
              <span className="grow settings-hint">{t("newTask.moreAgents", { count: folded })}</span>
            </button>
          </div>
        )}
      </div>
      {!__WEB__ && (
        <div className="settings-card">
          <label className="settings-row">
            <span className="grow">
              {t("update.agentCheck")}
              <span className="settings-hint">{t("update.agentCheckHint")}</span>
            </span>
            <input
              type="checkbox"
              className="switch"
              checked={checkUpdates ?? false}
              disabled={checkUpdates === null}
              onChange={(e) => {
                const on = e.target.checked;
                setCheckUpdates(on);
                setReleases((r) => r && { ...r, enabled: on });
                api.setCheckAgentUpdates(on).catch(onError);
              }}
            />
          </label>
        </div>
      )}
      {connected.length > 0 && (
        <>
          <div className="settings-card">
            <label className="settings-row">
              <span className="grow">{t("agentSettings.addOn")}</span>
              <select value={host?.id ?? ""} onChange={(e) => setWhere(e.target.value || undefined)}>
                <option value="">{t("agentSettings.thisComputer")}</option>
                {connected.map((h) => (
                  <option key={h.id} value={h.id}>
                    {h.name}
                  </option>
                ))}
              </select>
            </label>
            {host &&
              pluginsOn(host.id)
                .filter((p) => p.custom)
                .map((p) => (
                  <div key={`${host.id}\n${p.id}`} className="settings-row">
                    <AgentIcon kind={p.id} size={14} />
                    <span className="grow">
                      {p.name}
                      <span className="settings-hint">{t("agentSettings.addedOn", { host: host.name })}</span>
                    </span>
                    <RemoveAgent agent={p.id} host={host.id} onError={onError} />
                  </div>
                ))}
          </div>
        </>
      )}
      <AddAgent key={`add-${host?.id ?? ""}`} host={host?.id} onAdded={(id) => !host && setOpen(id)} onError={onError} />
      <AcpRegistry key={`acp-${host?.id ?? ""}`} host={host?.id} onAdded={(id) => !host && setOpen(id)} onError={onError} />
    </>
  );
}

/** Loads the agents again where one was added or removed. */
const reload = (host: string | undefined) => (host ? loadHostAgents(host) : loadPlugins());

/** Removes an agent added in Settings, on a second click within a few seconds. */
function RemoveAgent({ agent, host, onError }: { agent: string; host?: string; onError(err: unknown): void }) {
  const t = useT();
  const [confirming, setConfirming] = useState(false);
  useEffect(() => {
    if (!confirming) return;
    const timer = setTimeout(() => setConfirming(false), 4000);
    return () => clearTimeout(timer);
  }, [confirming]);
  const remove = () => {
    if (!confirming) {
      setConfirming(true);
      return;
    }
    api.removeAgent(agent, host).then(() => reload(host)).catch(onError);
  };
  return (
    <button className={`btn small${confirming ? " danger" : ""}`} onClick={remove}>
      <Trash2 size={13} strokeWidth={1.75} />
      {confirming ? t("agentSettings.removeConfirm") : t("agentSettings.remove")}
    </button>
  );
}

const NO_AGENT: CustomAgent = { name: "", command: "", prompt: "paste", promptFlag: "", fullAccess: "", acp: "" };

/**
 * Adds a command-line or ACP agent Duolo has no adapter for (written to `~/.duolo/agents`, docs/agents.md). With only
 * an ACP command, it runs only in chat mode.
 */
function AddAgent({ host, onAdded, onError }: { host?: string; onAdded(id: string): void; onError(err: unknown): void }) {
  const t = useT();
  const [draft, setDraft] = useState<CustomAgent | null>(null);
  const [busy, setBusy] = useState(false);
  if (!draft) {
    return (
      <div className="settings-actions">
        <span className="grow settings-hint">{t("agentSettings.addHint")}</span>
        <button className="btn small" onClick={() => setDraft(NO_AGENT)}>
          <Plus size={13} strokeWidth={2} />
          {t("agentSettings.add")}
        </button>
      </div>
    );
  }
  const set = (patch: Partial<CustomAgent>) => setDraft({ ...draft, ...patch });
  const terminal = !!draft.command.trim();
  const ready =
    !!draft.name.trim() &&
    (terminal || !!draft.acp.trim()) &&
    (!terminal || draft.prompt !== "flag" || !!draft.promptFlag.trim());
  const add = async () => {
    setBusy(true);
    try {
      const id = await api.addAgent(draft, host);
      await reload(host);
      setDraft(null);
      onAdded(id);
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <div className="settings-group-title">{t("agentSettings.addTitle")}</div>
      <div className="settings-card settings-form">
        <label className="settings-field">
          <span>{t("agentSettings.addName")}</span>
          <input value={draft.name} autoFocus placeholder="My Agent" onChange={(e) => set({ name: e.target.value })} />
        </label>
        <label className="settings-field">
          <span>{t("agentSettings.addCommand")}</span>
          <input
            value={draft.command}
            spellCheck={false}
            placeholder="my-agent --tui"
            onChange={(e) => set({ command: e.target.value })}
          />
          <span className="settings-hint">
            {quotesClosed(draft.command) ? t("agentSettings.addCommandHint") : t("agentSettings.argsUnclosed")}
          </span>
        </label>
        {terminal && (
          <label className="settings-row">
            <span className="grow">{t("agentSettings.addPrompt")}</span>
            <select value={draft.prompt} onChange={(e) => set({ prompt: e.target.value as CustomAgent["prompt"] })}>
              <option value="paste">{t("agentSettings.addPromptPaste")}</option>
              <option value="argument">{t("agentSettings.addPromptArgument")}</option>
              <option value="flag">{t("agentSettings.addPromptFlag")}</option>
            </select>
          </label>
        )}
        {terminal && draft.prompt === "flag" && (
          <label className="settings-field">
            <span>{t("agentSettings.addPromptOption")}</span>
            <input
              value={draft.promptFlag}
              spellCheck={false}
              placeholder="--prompt="
              onChange={(e) => set({ promptFlag: e.target.value })}
            />
          </label>
        )}
        {terminal && (
          <label className="settings-field">
            <span>{t("agentSettings.addFull", { mode: permissionName(t, "full") })}</span>
            <input
              value={draft.fullAccess}
              spellCheck={false}
              placeholder="--yolo"
              onChange={(e) => set({ fullAccess: e.target.value })}
            />
            <span className="settings-hint">{t("agentSettings.addFullHint")}</span>
          </label>
        )}
        <label className="settings-field">
          <span>{t("agentSettings.addAcp")}</span>
          <input
            value={draft.acp}
            spellCheck={false}
            placeholder="my-agent acp"
            onChange={(e) => set({ acp: e.target.value })}
          />
          <span className="settings-hint">
            {quotesClosed(draft.acp) ? t("agentSettings.addAcpHint") : t("agentSettings.argsUnclosed")}
          </span>
        </label>
        <div className="settings-form-actions">
          <button className="btn small" onClick={() => setDraft(null)}>
            {t("common.cancel")}
          </button>
          <button className="btn small primary" disabled={!ready || busy} onClick={() => void add()}>
            {t("agentSettings.addConfirm")}
          </button>
        </div>
      </div>
    </>
  );
}

/**
 * Agents from the ACP Registry (agentclientprotocol.com), added with one click: each runs only in chat mode, its own
 * build downloaded for this system, or run through npx / uvx (`crates/duolo-engine/src/acp_registry.rs`).
 */
function AcpRegistry({ host, onAdded, onError }: { host?: string; onAdded(id: string): void; onError(err: unknown): void }) {
  const t = useT();
  const [list, setList] = useState<AcpListing[] | "loading" | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  // What was added is gone once removed (here, below, or elsewhere): it can be added again.
  usePluginsRevision();
  const addedAs = (entry: AcpListing) =>
    entry.added && pluginsOn(host).some((p) => p.id === entry.added) ? entry.added : null;
  const browse = () => {
    setList("loading");
    api.acpRegistry(host).then(setList, (err) => {
      setList(null);
      onError(err);
    });
  };
  if (list === null) {
    return (
      <div className="settings-actions">
        <span className="grow settings-hint">{t("agentSettings.acpHint")}</span>
        <button className="btn small" onClick={browse}>
          {t("agentSettings.acpBrowse")}
        </button>
      </div>
    );
  }
  const add = async (entry: AcpListing) => {
    setAdding(entry.id);
    try {
      const id = await api.addAcpAgent(entry.id, host);
      await reload(host);
      setList((l) => (Array.isArray(l) ? l.map((e) => (e.id === entry.id ? { ...e, added: id } : e)) : l));
      onAdded(id);
    } catch (err) {
      onError(err);
    } finally {
      setAdding(null);
    }
  };
  return (
    <>
      <div className="settings-group-title">{t("agentSettings.acpTitle")}</div>
      {list === "loading" ? (
        <p className="settings-hint">{t("common.pleaseWait")}</p>
      ) : (
        <div className="settings-card">
          {list.map((entry) => (
            <div key={entry.id} className="settings-row">
              {addedAs(entry) ? <AgentIcon kind={addedAs(entry)!} size={14} /> : <span className="agent-icon agent-mask" style={{ width: 14, height: 14 }} />}
              <span className="grow">
                {entry.name}
                <span className="settings-hint">{entry.description || entry.version}</span>
              </span>
              {addedAs(entry) ? (
                <span className="settings-hint">{t("agentSettings.acpAdded")}</span>
              ) : !entry.via ? (
                <span className="settings-hint">{t("agentSettings.acpNotHere")}</span>
              ) : (
                <button className="btn small" disabled={adding !== null} onClick={() => void add(entry)}>
                  {adding === entry.id ? t("agentSettings.acpAdding") : t("agentSettings.addConfirm")}
                </button>
              )}
            </div>
          ))}
        </div>
      )}
      <p className="settings-hint settings-after">{t("agentSettings.acpChatOnly")}</p>
    </>
  );
}

function AgentLaunch({
  agent,
  option,
  check,
  latest: newest,
  name,
  custom,
  chatOnly,
  settings,
  open,
  onToggle,
  onSave,
  onRefreshEnv,
  onError,
}: {
  agent: string;
  /** What the environment check found; undefined while it runs or for one it doesn't list. */
  option: AgentOption | undefined;
  /** The same check as it came, for the installed version and whether Duolo can run its own update. */
  check: Check | undefined;
  /** Its newest release, when the background check is on and found one. */
  latest: string | undefined;
  name: string;
  custom: boolean;
  /** Its extra arguments would go only to a terminal it doesn't have. */
  chatOnly: boolean;
  settings: LaunchSettings;
  open: boolean;
  onToggle(): void;
  onSave(next: LaunchSettings): void;
  onRefreshEnv(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  // 编辑中的参数和环境变量，离开输入框时保存。
  const [args, setArgs] = useState(settings.agentArgs[agent] ?? "");
  const [env, setEnv] = useState(() => envText(settings.agentEnv[agent]));
  const own = settings.agentPermissions[agent];
  const levels = permissionsOf(agent);
  const badEnv = parseEnv(env).bad;

  const setPermission = (value: string) => {
    const agentPermissions = { ...settings.agentPermissions };
    if (value === "") delete agentPermissions[agent];
    else agentPermissions[agent] = value as Permission;
    onSave({ ...settings, agentPermissions });
  };
  /** Saves what was typed into the arguments and environment boxes, when it differs from what's saved. */
  const flush = (current: { settings: LaunchSettings; args: string; env: string }) => {
    const { settings: saved } = current;
    const vars = parseEnv(current.env).vars;
    const argsChanged = (saved.agentArgs[agent] ?? "") !== current.args;
    const envChanged = JSON.stringify(vars) !== JSON.stringify(saved.agentEnv[agent] ?? {});
    if (!argsChanged && !envChanged) return;
    onSave({
      ...saved,
      ...(argsChanged && { agentArgs: { ...saved.agentArgs, [agent]: current.args } }),
      ...(envChanged && { agentEnv: { ...saved.agentEnv, [agent]: vars } }),
    });
  };
  const saveArgs = () => flush({ settings, args, env });
  const saveEnv = saveArgs;
  // Closing settings doesn't blur the box first: save on the way out too.
  const latest = useRef({ settings, args, env });
  latest.current = { settings, args, env };
  const flushRef = useRef(flush);
  flushRef.current = flush;
  useEffect(() => () => flushRef.current(latest.current), []);

  const sameAsAll = t("agentSettings.sameAsAll", { mode: permissionName(t, settings.permission) });
  const envCount = Object.keys(settings.agentEnv[agent] ?? {}).length;
  const summary = [
    own ? permissionName(t, own) : sameAsAll,
    (settings.agentArgs[agent] ?? "").trim() && t("agentSettings.withArgs"),
    envCount > 0 && t("agentSettings.envCount", { count: envCount }),
  ]
    .filter(Boolean)
    .join(" · ");
  // Not installed at all (one too old is installed, only behind).
  const missing = !!option && !option.installed && !option.tooOld;
  // One the user added says itself what it runs.
  const locatable = missing && !custom && !__WEB__ ? option : undefined;
  const forgetLocation = () => api.setAgentLocation(agent, null).then(onRefreshEnv, onError);
  const version = option?.installed ? (check?.version ?? "") : "";
  const newer = !!version && !!newest && isOlder(version, newest);
  const status = !option
    ? summary
    : option.tooOld
      ? t("newTask.tooOld", option.tooOld)
      : !option.installed
        ? option.app
          ? t("newTask.appInstalled", { app: option.app })
          : option.part
            ? t("env.partInstalled", option.part)
            : t("newTask.notInstalled")
        : [
            option.signedIn === false && t("setup.notSignedIn"),
            newer ? t("settings.agentNewer", { version, latest: newest! }) : version,
            option.part && t("env.chatOnly", option.part),
            summary,
          ]
            .filter(Boolean)
            .join(" · ");
  // One thing to do, the most needed first: install or update one too old, sign in, update to a newer release, then
  // install the terminal interface of one that only chats.
  const action = !option
    ? null
    : canSetUp(option)
      ? option.tooOld
        ? { label: t("setup.update"), title: t("setup.updateTitle", { agent: name }), run: () => requestSetup(agent) }
        : { label: t("setup.install"), title: t("setup.installTitle", { agent: name }), run: () => requestSetup(agent) }
      : option.installed && option.signedIn === false && option.canSignIn
        ? { label: t("setup.signIn"), title: t("setup.signInTitle", { agent: name }), run: () => requestSetup(agent) }
        : newer && check?.updatable
          ? { label: t("setup.update"), title: t("setup.updateTitle", { agent: name }), run: () => requestAgentUpdate(agent) }
          : option.installed && option.part && option.canInstall
            ? { label: t("setup.install"), title: t("setup.installTitle", { agent: option.part.command }), run: () => requestInstall(agent) }
            : null;

  return (
    <div className={`settings-fold ${missing ? "is-missing" : ""}`}>
      <div className="settings-fold-top">
        <button className="settings-fold-head" aria-expanded={open} onClick={onToggle}>
          <AgentIcon kind={agent} size={14} />
          <span className="grow">
            {name}
            <span className="settings-hint">{status}</span>
          </span>
          <ChevronRight size={13} strokeWidth={2} className={open ? "is-open" : ""} />
        </button>
        {locatable && !open && <LocateAgent icon agent={locatable} onLocated={onRefreshEnv} onError={onError} />}
        {action && (
          <button className="btn small" title={action.title} aria-label={action.title} onClick={action.run}>
            {action.label}
          </button>
        )}
      </div>
      {open && (
        <div className="settings-fold-body">
          {missing && option.install && (
            <div className="settings-row">
              <code className="grow settings-install">{option.install}</code>
              <CopyCommand command={option.install} />
            </div>
          )}
          {locatable && (
            <div className="settings-row">
              <span className="grow settings-hint">{t("agentLocate.hint")}</span>
              <LocateAgent agent={locatable} onLocated={onRefreshEnv} onError={onError} />
            </div>
          )}
          {check?.location && (
            <div className="settings-row">
              <code className="grow settings-install">{check.location}</code>
              <button
                className="icon-btn"
                title={t("agentLocate.forget")}
                aria-label={t("agentLocate.forget")}
                onClick={() => void forgetLocation()}
              >
                <X size={13} strokeWidth={1.75} />
              </button>
            </div>
          )}
          <label className="settings-row">
            <span className="grow">{t("agentSettings.permissionOf", { agent: name })}</span>
            <select value={own ?? ""} onChange={(e) => setPermission(e.target.value)}>
              <option value="">{sameAsAll}</option>
              {levels.map((p) => (
                <option key={p} value={p}>
                  {permissionName(t, p)}
                </option>
              ))}
            </select>
          </label>
          {!levels.includes(agentPermission(settings, agent)) && (
            <span className="settings-hint">
              {t("agentSettings.unsupported", { agent: name, mode: permissionName(t, agentPermission(settings, agent)) })}
            </span>
          )}
          {!chatOnly && (
          <label className="settings-field">
            <span>{t("agentSettings.args")}</span>
            <input
              value={args}
              spellCheck={false}
              placeholder={t("agentSettings.argsPlaceholder")}
              onChange={(e) => setArgs(e.target.value)}
              onBlur={saveArgs}
            />
            <span className="settings-hint">
              {quotesClosed(args) ? t("agentSettings.argsHint") : t("agentSettings.argsUnclosed")}
            </span>
          </label>
          )}
          <label className="settings-field">
            <span>{t("agentSettings.env")}</span>
            <textarea
              value={env}
              rows={Math.max(2, env.split("\n").length)}
              spellCheck={false}
              placeholder={t("agentSettings.envPlaceholder")}
              onChange={(e) => setEnv(e.target.value)}
              onBlur={saveEnv}
            />
            <span className="settings-hint">
              {badEnv.length > 0 ? t("agentSettings.envInvalid", { lines: badEnv.join(", ") }) : t("agentSettings.envHint")}
            </span>
          </label>
          {custom && (
            <div className="settings-row">
              <span className="grow settings-hint">{t(chatOnly ? "agentSettings.customChatHint" : "agentSettings.customHint")}</span>
              <RemoveAgent agent={agent} onError={onError} />
            </div>
          )}
        </div>
      )}
    </div>
  );
}

const envText = (vars: Record<string, string> | undefined) =>
  Object.entries(vars ?? {})
    .map(([k, v]) => `${k}=${v}`)
    .join("\n");

/** 每行一个 `名字=值`；名字不合法的行记下行号，不保存。 */
function parseEnv(text: string) {
  const vars: Record<string, string> = {};
  const bad: number[] = [];
  text.split("\n").forEach((line, i) => {
    if (!line.trim()) return;
    const at = line.indexOf("=");
    const name = at > 0 ? line.slice(0, at).trim() : "";
    if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) vars[name] = line.slice(at + 1);
    else bad.push(i + 1);
  });
  return { vars, bad };
}
