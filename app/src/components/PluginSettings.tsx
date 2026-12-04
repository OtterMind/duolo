// Settings → Plugins (docs/plugin-p0.md, "Desktop UI"): every plugin with a switch; open one to see what it
// may do, its problems, crashes and log. Turning on a plugin that runs code asks for consent first.

import { useCallback, useEffect, useState } from "react";
import { ChevronDown, ChevronRight, FolderOpen, RefreshCw } from "lucide-react";

import { useT } from "../i18n";
import { api, type PluginInfo, type PluginsView } from "../lib/api";
import { isMac } from "../lib/platform";
import { CapabilityList, PluginConsent } from "./PluginConsent";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

/** Whether turning `plugin` on needs the consent dialog. */
export function needsConsent(plugin: PluginInfo) {
  return plugin.execution !== "data" && (plugin.consent === "needed" || plugin.consent === "changed");
}

export function PluginSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [view, setView] = useState<PluginsView | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [asking, setAsking] = useState<PluginInfo | null>(null);
  const load = useCallback(() => void api.plugins().then(setView, onError), [onError]);
  useEffect(load, [load]);
  // Running state and crashes change while the page is open.
  useEffect(() => {
    const timer = window.setInterval(load, 3000);
    return () => window.clearInterval(timer);
  }, [load]);

  const toggle = (plugin: PluginInfo, on: boolean) => {
    if (on && (needsConsent(plugin) || (plugin.needsNode && view?.node?.state !== "ready"))) {
      setAsking(plugin);
      return;
    }
    (on ? api.pluginEnable(plugin.id, plugin.fingerprint) : api.pluginDisable(plugin.id)).then(load, (err) => {
      // It may have changed meanwhile (`pluginChanged`): show it as it is now.
      load();
      onError(err);
    });
  };

  if (!view) return null;
  const { plugins } = view;
  return (
    <>
      {view.node?.state === "downloading" && <p role="status" className="settings-hint">{t("plugin.node.downloading", {
        version: view.node.version, percent: Math.min(100, Math.floor(100 * view.node.done / view.node.size)),
      })}</p>}
      {view.node?.state === "failed" && <p role="alert" className="settings-note">
        {view.node.error} <button className="btn small" onClick={() => void api.pluginInstallNode().then(load, onError)}>{t("plugin.node.retry")}</button>
      </p>}
      {view.safe && <p className="settings-note plugin-safe">{t("plugin.safeMode")}</p>}
      {plugins.length === 0 && <p className="settings-hint">{t("plugin.empty", { dir: view.dir })}</p>}
      {plugins.length > 0 && (
        <div className="settings-card">
          {plugins.map((plugin) => (
            <PluginRow
              key={`${plugin.origin}:${plugin.id}:${plugin.dir ?? ""}`}
              plugin={plugin}
              open={open === plugin.id}
              onOpen={() => setOpen((o) => (o === plugin.id ? null : plugin.id))}
              onToggle={(on) => toggle(plugin, on)}
              onError={onError}
            />
          ))}
        </div>
      )}
      {asking && (
        <PluginConsent
          plugin={asking}
          node={view.node}
          onDone={() => {
            setAsking(null);
            load();
          }}
          onError={onError}
        />
      )}
    </>
  );
}

function PluginRow({
  plugin,
  open,
  onOpen,
  onToggle,
  onError,
}: {
  plugin: PluginInfo;
  open: boolean;
  onOpen(): void;
  onToggle(on: boolean): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const origin = {
    builtin: t("plugin.origin.builtin"),
    user: t("plugin.origin.user"),
    dev: t("plugin.origin.dev"),
  }[plugin.origin];
  const errors = plugin.problems.filter((p) => p.error).length;
  return (
    <div className="plugin-item">
      <div className="settings-row plugin-row">
        <button className="plugin-open" onClick={onOpen} aria-expanded={open}>
          {open ? <ChevronDown {...ICON} /> : <ChevronRight {...ICON} />}
          <span className="grow plugin-title">
            <span className="plugin-name">{plugin.name}</span>
            <span className="meta">
              {[plugin.id, plugin.version, origin].filter(Boolean).join(" · ")}
              {plugin.running && <span className="plugin-running">{t("plugin.running")}</span>}
              {errors > 0 && <span className="plugin-errors">{t("plugin.statusProblems", { count: errors })}</span>}
            </span>
          </span>
        </button>
        <input
          type="checkbox"
          className="switch"
          title={t("plugin.toggle")}
          aria-label={t("plugin.toggle")}
          checked={plugin.enabled}
          disabled={!plugin.ok}
          onChange={(e) => onToggle(e.target.checked)}
        />
      </div>
      {open && <PluginDetails plugin={plugin} onError={onError} />}
    </div>
  );
}

function PluginDetails({ plugin, onError }: { plugin: PluginInfo; onError(err: unknown): void }) {
  const t = useT();
  const [log, setLog] = useState<string[] | null>(null);
  const loadLog = useCallback(() => void api.pluginLog(plugin.id).then(setLog, onError), [plugin.id, onError]);
  useEffect(loadLog, [loadLog]);
  return (
    <div className="plugin-details">
      {plugin.description && <p>{plugin.description}</p>}
      {plugin.consent === "changed" && <p className="settings-note">{t("plugin.consentChanged")}</p>}
      {plugin.problems.length > 0 && (
        <>
          <div className="plugin-heading">{t("plugin.problems")}</div>
          <ul className="plugin-problems">
            {plugin.problems.map((p, i) => (
              <li key={i} className={p.error ? "is-error" : "is-warning"}>
                {t("plugin.problemLine", { severity: t(p.error ? "plugin.error" : "plugin.warning"), message: p.message })}
              </li>
            ))}
          </ul>
        </>
      )}
      {plugin.execution !== "data" && plugin.execution !== "" && (
        <>
          <div className="plugin-heading">{t("plugin.capabilities")}</div>
          <CapabilityList capabilities={plugin.capabilityInfo} />
        </>
      )}
      {plugin.crashes > 0 && <p className="plugin-errors">{t("plugin.crashes", { count: plugin.crashes })}</p>}
      {plugin.execution === "program" && (
        <>
          <div className="plugin-heading">
            <span className="grow">{t("plugin.log")}</span>
            <button className="icon-btn" title={t("plugin.refreshLog")} aria-label={t("plugin.refreshLog")} onClick={loadLog}>
              <RefreshCw {...ICON} />
            </button>
          </div>
          <pre className="plugin-log">{log && log.length > 0 ? log.join("\n") : t("plugin.logEmpty")}</pre>
        </>
      )}
      {plugin.dir && (
        <button className="btn small" onClick={() => void api.reveal(plugin.dir!).catch(onError)}>
          <FolderOpen {...ICON} />
          {t(isMac ? "task.reveal" : "task.openFolder")}
        </button>
      )}
    </div>
  );
}
