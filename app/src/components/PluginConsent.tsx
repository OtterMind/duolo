// The consent dialog shown before turning on a plugin that runs code (docs/plugin-p0.md, "Desktop UI").
// It lists what the plugin may do through Duolo and says plainly that the program itself is not sandboxed.

import { useEffect, useRef, useState } from "react";

import { useT, type MessageKey, type Translate } from "../i18n";
import { api, type PluginInfo, type PluginNode } from "../lib/api";
import { useModalFocus } from "../lib/modal";

/** Texts of the fixed capabilities; `net:<domain>` is handled separately. */
const CAPABILITY_TEXT: Record<string, MessageKey> = {
  "task:read": "plugin.capability.taskRead",
  "task:create": "plugin.capability.taskCreate",
  "task:write": "plugin.capability.taskWrite",
  "agent:send": "plugin.capability.agentSend",
  "storage:own": "plugin.capability.storageOwn",
  notify: "plugin.capability.notify",
  schedule: "plugin.capability.schedule",
  "hooks:transform": "plugin.capability.hooksTransform",
  "terminal:open": "plugin.capability.terminalOpen",
  "ui:actions": "plugin.capability.uiActions",
};

/** Capabilities that act for the user in ways they might not expect; only development plugins get them. */
const HIGH_RISK = new Set(["agent:send"]);

/** What a capability lets a plugin do, in the user's language. Unknown names are shown as they are. */
export function capabilityText(t: Translate, name: string) {
  if (name.startsWith("net:")) return t("plugin.capability.net", { domain: name.slice(4) });
  const key = CAPABILITY_TEXT[name];
  return key ? t(key) : name;
}

/** The list of what a plugin may do, with high-risk ones marked. */
export function CapabilityList({ capabilities }: { capabilities: string[] }) {
  const t = useT();
  if (capabilities.length === 0) return <p className="settings-hint">{t("plugin.noCapabilities")}</p>;
  return (
    <ul className="plugin-caps">
      {capabilities.map((name) => (
        <li key={name}>
          {capabilityText(t, name)}
          {HIGH_RISK.has(name) && <span className="plugin-risk">{t("plugin.highRisk")}</span>}
        </li>
      ))}
    </ul>
  );
}

/** Asks before turning `plugin` on; turns it on when the user agrees. ↵ agrees, Esc cancels. */
export function PluginConsent({
  plugin,
  node,
  onDone,
  onError,
}: {
  plugin: PluginInfo;
  node: PluginNode | null;
  onDone(enabled: boolean): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [running, setRunning] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  useModalFocus(button);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onDone(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone]);

  const agree = async () => {
    setRunning(true);
    try {
      await api.pluginEnable(plugin.id);
      onDone(true);
    } catch (err) {
      onError(err);
      onDone(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={() => onDone(false)}>
      <div className="dialog plugin-consent" role="dialog" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{t("plugin.consentTitle", { name: plugin.name })}</h2>
        <p>{t("plugin.consentProgram", { name: plugin.name })}</p>
        {plugin.needsNode && node && (node.state === "missing" || node.state === "failed") && <p>{t("plugin.node.needed", {
          version: node.version, size: new Intl.NumberFormat(undefined, { style: "unit", unit: "megabyte", maximumFractionDigits: 1 }).format(node.size / 1e6),
        })}</p>}
        {plugin.needsNode && node?.state === "unsupported" && <p>{t("plugin.node.unsupported")}</p>}
        <CapabilityList capabilities={plugin.capabilities} />
        <p className="settings-hint">{t("plugin.enableHonest")}</p>
        <div className="dialog-actions">
          <button className="btn" onClick={() => onDone(false)}>
            {t("common.cancel")}
          </button>
          <button ref={button} className="btn primary" disabled={running || (plugin.needsNode && node?.state === "unsupported")} onClick={() => void agree()}>
            {running ? t("common.pleaseWait") : t("plugin.consentConfirm")}
          </button>
        </div>
      </div>
    </div>
  );
}
