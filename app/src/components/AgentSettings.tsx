import { useEffect, useRef, useState } from "react";
import { ChevronRight, TriangleAlert } from "lucide-react";

import { useT } from "../i18n";
import type { LaunchSettings, Permission } from "../lib/api";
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
import { agentEnabled, allPlugins } from "../lib/plugins";
import { AgentIcon } from "./AgentIcon";

/**
 * 设置里的"Agent"：不问你能做多少事（所有 Agent 一起设，五档直接列出来），每种 Agent 单独的权限、启动时多带的参数和
 * 环境变量（收起时一行摘要，点开再改）。规则见 `crates/duolo-engine/src/permissions.rs`。
 */
export function AgentSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [settings, setSettings] = useState<LaunchSettings | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const agents = allPlugins().filter((p) => p.id !== "shell" && agentEnabled(p.id));

  useEffect(() => {
    loadLaunchSettings().then(setSettings, onError);
  }, [onError]);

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
        {agents.map((p) => (
          <AgentLaunch
            key={p.id}
            agent={p.id}
            name={p.name}
            settings={settings}
            open={open === p.id}
            onToggle={() => setOpen((o) => (o === p.id ? null : p.id))}
            onSave={save}
          />
        ))}
      </div>
    </>
  );
}

function AgentLaunch({
  agent,
  name,
  settings,
  open,
  onToggle,
  onSave,
}: {
  agent: string;
  name: string;
  settings: LaunchSettings;
  open: boolean;
  onToggle(): void;
  onSave(next: LaunchSettings): void;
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

  return (
    <div className="settings-fold">
      <button className="settings-fold-head" aria-expanded={open} onClick={onToggle}>
        <AgentIcon kind={agent} size={14} />
        <span className="grow">
          {name}
          <span className="settings-hint">{summary}</span>
        </span>
        <ChevronRight size={13} strokeWidth={2} className={open ? "is-open" : ""} />
      </button>
      {open && (
        <div className="settings-fold-body">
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
