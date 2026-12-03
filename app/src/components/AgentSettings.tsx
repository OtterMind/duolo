import { useEffect, useState } from "react";
import { TriangleAlert } from "lucide-react";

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
 * 设置里的"Agent"：不问你能做多少事（所有 Agent 一起设，也可以单独设某一种），每种 Agent 启动时多带的参数和环境变量。
 * 规则见 `crates/duolo-engine/src/permissions.rs`。
 */
export function AgentSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [settings, setSettings] = useState<LaunchSettings | null>(null);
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
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">
            {t("agentSettings.permission")}
            <span className="settings-hint">{permissionHint(t, settings.permission)}</span>
          </span>
          <select
            value={settings.permission}
            onChange={(e) => save({ ...settings, permission: e.target.value as Permission })}
          >
            {PERMISSIONS.map((p) => (
              <option key={p} value={p}>
                {permissionName(t, p)}
              </option>
            ))}
          </select>
        </label>
      </div>
      {settings.permission === "full" && (
        <div className="settings-note">
          <TriangleAlert size={13} strokeWidth={1.75} />
          <span className="grow">{t("agentSettings.fullWarning")}</span>
        </div>
      )}
      <p className="settings-hint account-intro">{t("agentSettings.scheduled")}</p>
      {agents.map((p) => (
        <AgentLaunch key={p.id} agent={p.id} name={p.name} settings={settings} onSave={save} />
      ))}
    </>
  );
}

function AgentLaunch({
  agent,
  name,
  settings,
  onSave,
}: {
  agent: string;
  name: string;
  settings: LaunchSettings;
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
  const saveArgs = () => {
    if ((settings.agentArgs[agent] ?? "") === args) return;
    onSave({ ...settings, agentArgs: { ...settings.agentArgs, [agent]: args } });
  };
  const saveEnv = () => {
    const vars = parseEnv(env).vars;
    if (JSON.stringify(vars) === JSON.stringify(settings.agentEnv[agent] ?? {})) return;
    onSave({ ...settings, agentEnv: { ...settings.agentEnv, [agent]: vars } });
  };

  return (
    <div className="settings-card account-group">
      <div className="account-head">
        <AgentIcon kind={agent} size={14} />
        <span className="grow">{name}</span>
        <select
          className="agent-permission"
          value={own ?? ""}
          aria-label={t("agentSettings.permissionOf", { agent: name })}
          onChange={(e) => setPermission(e.target.value)}
        >
          <option value="">
            {t("agentSettings.sameAsAll", { mode: permissionName(t, settings.permission) })}
          </option>
          {levels.map((p) => (
            <option key={p} value={p}>
              {permissionName(t, p)}
            </option>
          ))}
        </select>
      </div>
      {!levels.includes(agentPermission(settings, agent)) && (
        <span className="settings-hint agent-launch-hint">
          {t("agentSettings.unsupported", { agent: name, mode: permissionName(t, agentPermission(settings, agent)) })}
        </span>
      )}
      <div className="settings-words agent-launch">
        <input
          value={args}
          spellCheck={false}
          placeholder={t("agentSettings.argsPlaceholder")}
          aria-label={t("agentSettings.args")}
          onChange={(e) => setArgs(e.target.value)}
          onBlur={saveArgs}
        />
        <span className="settings-hint">
          {quotesClosed(args) ? t("agentSettings.argsHint") : t("agentSettings.argsUnclosed")}
        </span>
      </div>
      <div className="settings-words agent-launch">
        <textarea
          value={env}
          rows={Math.max(1, env.split("\n").length)}
          spellCheck={false}
          placeholder={t("agentSettings.envPlaceholder")}
          aria-label={t("agentSettings.env")}
          onChange={(e) => setEnv(e.target.value)}
          onBlur={saveEnv}
        />
        <span className="settings-hint">
          {badEnv.length > 0 ? t("agentSettings.envInvalid", { lines: badEnv.join(", ") }) : t("agentSettings.envHint")}
        </span>
      </div>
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
